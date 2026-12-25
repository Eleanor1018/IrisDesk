package app.irisdesk.mobile

import android.content.Context
import android.os.Build
import android.os.UserManager
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.io.File
import java.io.FileNotFoundException
import java.nio.charset.CharacterCodingException
import java.security.KeyStore
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

private const val ALIAS = "IrisDesk.devices.v1"
private const val NONCE_BYTES = 12
private const val SEED_BYTES = 32
private val PEER_ID = Regex("[0-9a-f]{64}")

/** Only verified public keys and a local identity belong in the encrypted file.
 * Invitations, online status and grants are deliberately absent from its schema. */
internal class Account(
    val seed: ByteArray,
    val server: String,
    val peers: List<SavedComputer>,
) {
    init {
        require(seed.size == SEED_BYTES && Connection.validServer(server))
        require(peers.size in 1..128 && peers.distinctBy { it.id }.size == peers.size)
        require(peers.all { PEER_ID.matches(it.id) && Connection.validName(it.name) })
    }

    fun encode(): ByteArray {
        val records = JSONArray()
        peers.forEach { records.put(JSONObject().put("id", it.id).put("name", it.name)) }
        val json = JSONObject().put("server", server).put("peers", records)
        return seed + json.toString().encodeToByteArray()
    }

    companion object {
        fun decode(bytes: ByteArray): Account {
            val json = JSONObject(bytes.decodeToString(SEED_BYTES, throwOnInvalidSequence = true))
            val records = json.getJSONArray("peers")
            require(records.length() in 1..128)
            val peers = List(records.length()) { i ->
                val item = records.getJSONObject(i)
                SavedComputer(item.getString("id"), item.getString("name"))
            }
            return Account(bytes.copyOf(SEED_BYTES), json.getString("server"), peers)
        }
    }
}

internal class PairingDamaged : Exception()

// A locked phone, an unavailable provider or an I/O failure never qualifies.
internal fun permanentFailure(error: Exception): Boolean =
    generateSequence<Throwable>(error) { it.cause }.take(8).any {
        it is PairingDamaged || it is AEADBadTagException || it is KeyPermanentlyInvalidatedException ||
            (Build.VERSION.SDK_INT >= 33 && it is android.security.KeyStoreException &&
                !it.isTransientFailure && it.numericErrorCode in setOf(
                    android.security.KeyStoreException.ERROR_KEY_CORRUPTED,
                    android.security.KeyStoreException.ERROR_KEY_DOES_NOT_EXIST,
                ))
    }

// Re-read after the user's confirmation. If storage has since recovered,
// resume with the original identity. Recheck the foreground after slow I/O.
internal fun loadPairing(
    read: () -> Account?,
    delete: () -> Unit,
    confirmed: (() -> Boolean)? = null,
): Account? {
    try {
        return read()
    } catch (e: Exception) {
        if (!permanentFailure(e)) throw e
        if (confirmed?.invoke() != true) throw PairingDamaged()
        delete()
        return null
    }
}

/** All operations run on the same serial executor as the directory. */
internal class DeviceStore(context: Context) {
    private val file = AtomicFile(File(context.noBackupFilesDir, "devices.v1"))
    private val users = context.getSystemService(UserManager::class.java)
    private fun keyStore() = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    private fun key(create: Boolean): SecretKey {
        val store = keyStore()
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        check(!store.containsAlias(ALIAS))
        if (!create || file.baseFile.exists()) {
            check(users?.isUserUnlocked == true)
            throw PairingDamaged()
        }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        generator.init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setKeySize(256)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .build(),
        )
        return generator.generateKey()
    }

    fun read(confirmed: (() -> Boolean)? = null) =
        loadPairing(::readAccount, { deleteDamaged(confirmed) }, confirmed)

    private fun deleteDamaged(confirmed: (() -> Boolean)?) {
        val store = keyStore()
        val exists = store.containsAlias(ALIAS)
        check(users?.isUserUnlocked == true)
        if (confirmed?.invoke() != true) throw PairingDamaged()
        // Remove the key first. If file removal fails, the next read can
        // still identify the unusable profile and offer another reset.
        if (exists) store.deleteEntry(ALIAS)
        check(!store.containsAlias(ALIAS))
        save(null)
    }

    private fun readAccount(): Account? {
        check(users?.isUserUnlocked == true)
        val input = try {
            file.openRead()
        } catch (e: FileNotFoundException) {
            if (file.baseFile.exists()) throw e
            // Forgetting the last computer may leave a wrapping key. An
            // invalid one would prevent saving the very next pairing.
            if (keyStore().containsAlias(ALIAS)) {
                Cipher.getInstance("AES/GCM/NoPadding").init(Cipher.ENCRYPT_MODE, key(false))
            }
            return null
        }
        val data = input.use {
            val size = it.channel.size()
            if (size !in 61L..131072L) throw PairingDamaged()
            it.readBytes().also { bytes -> check(bytes.size.toLong() == size) }
        }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key(false), GCMParameterSpec(128, data, 0, NONCE_BYTES))
        val bytes = cipher.doFinal(data, NONCE_BYTES, data.size - NONCE_BYTES)
        return try {
            Account.decode(bytes)
        } catch (_: JSONException) {
            throw PairingDamaged()
        } catch (_: CharacterCodingException) {
            throw PairingDamaged()
        } catch (_: IllegalArgumentException) {
            throw PairingDamaged()
        } finally {
            bytes.fill(0)
        }
    }

    fun save(next: Account?) {
        if (next == null) {
            file.delete()
            check(!file.baseFile.exists())
            return
        }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, key(true))
        check(cipher.iv.size == NONCE_BYTES)
        val bytes = next.encode()
        val data = try { cipher.iv + cipher.doFinal(bytes) } finally { bytes.fill(0) }
        val output = file.startWrite()
        try {
            output.write(data)
            file.finishWrite(output)
        } catch (cause: Throwable) {
            file.failWrite(output)
            throw cause
        }
        check(file.readFully().contentEquals(data))
    }
}
