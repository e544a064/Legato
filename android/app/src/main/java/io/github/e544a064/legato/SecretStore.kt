package io.github.e544a064.legato

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

object SecretStore {
	private const val PREFS_NAME = "legato_secrets"
	private const val KEY_ALIAS = "legato_master_key"
	private const val GCM_TAG_BITS = 128

	private fun preferences(context: Context) = context.getSharedPreferences(
		PREFS_NAME,
		Context.MODE_PRIVATE
	)

	private fun key(): SecretKey {
		val keyStore = KeyStore.getInstance("AndroidKeyStore").apply {
			load(null)
		}
		val existing = keyStore.getKey(KEY_ALIAS, null) as? SecretKey
		if (existing != null) {
			return existing
		}
		val generator = KeyGenerator.getInstance(
			KeyProperties.KEY_ALGORITHM_AES,
			"AndroidKeyStore"
		)
		val spec = KeyGenParameterSpec.Builder(
			KEY_ALIAS,
			KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
		)
		.setBlockModes(KeyProperties.BLOCK_MODE_GCM)
		.setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
		.setKeySize(256)
		.build()
		generator.init(spec)
		return generator.generateKey()
	}

	fun get(context: Context, keyName: String): String? {
		val stored = preferences(context).getString(keyName, null) ?: return null
		val parts = stored.split(':')
		if (parts.size != 2) {
			return null
		}
		val iv = Base64.decode(parts[0], Base64.NO_WRAP)
		val encrypted = Base64.decode(parts[1], Base64.NO_WRAP)
		val cipher = Cipher.getInstance("AES/GCM/NoPadding")
		cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(GCM_TAG_BITS, iv))
		return String(cipher.doFinal(encrypted), Charsets.UTF_8)
	}

	fun set(context: Context, keyName: String, value: String) {
		val cipher = Cipher.getInstance("AES/GCM/NoPadding")
		cipher.init(Cipher.ENCRYPT_MODE, key())
		val iv = cipher.iv
		val encrypted = cipher.doFinal(value.toByteArray(Charsets.UTF_8))
		val stored = Base64.encodeToString(iv, Base64.NO_WRAP) + ":" +
			Base64.encodeToString(encrypted, Base64.NO_WRAP)
		if (!preferences(context).edit().putString(keyName, stored).commit()) {
			throw IllegalStateException("could not persist credential")
		}
	}

	fun delete(context: Context, keyName: String) {
		if (!preferences(context).edit().remove(keyName).commit()) {
			throw IllegalStateException("could not delete credential")
		}
	}
}
