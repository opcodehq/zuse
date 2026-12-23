package sh.zuse.android

import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.AtomicFile
import java.io.File
import java.security.KeyStore
import java.security.MessageDigest
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.encodeToString
import sh.zuse.core.*

/** Atomic encrypted files in noBackupFilesDir, bound to a non-exportable Android Keystore key. */
class Vault(context: Context) {
    private val directory = File(context.noBackupFilesDir, "native-v1").apply { mkdirs() }
    private val lock = Mutex()
    private val key: SecretKey by lazy {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey("zuse.native.storage", null) as? SecretKey)
            ?: KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
                .apply {
                    init(
                        KeyGenParameterSpec.Builder(
                                "zuse.native.storage",
                                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
                            )
                            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                            .setKeySize(256)
                            .build()
                    )
                }
                .generateKey()
    }

    private fun file(identity: String) =
        AtomicFile(
            File(
                directory,
                MessageDigest.getInstance("SHA-256").digest(identity.toByteArray()).joinToString(
                    ""
                ) {
                    "%02x".format(it)
                },
            )
        )

    private fun readUnsafe(identity: String): String? {
        val file = file(identity)
        if (!file.baseFile.exists()) return null
        val bytes = file.readFully()
        require(bytes.size >= 28) { "The encrypted record is damaged." }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, bytes.copyOfRange(0, 12)))
        cipher.updateAAD(identity.toByteArray())
        return cipher.doFinal(bytes.copyOfRange(12, bytes.size)).toString(Charsets.UTF_8)
    }

    /** Every identity with a record, so account data can be told apart from a computer's. */
    private var index: MutableSet<String>? = null

    private fun indexUnsafe(): MutableSet<String> =
        index
            ?: (readUnsafe(INDEX)
                    ?.let { runCatching { WireJson.decodeFromString<Set<String>>(it) }.getOrNull() }
                    .orEmpty()
                    .toMutableSet())
                .also { index = it }

    private fun writeUnsafe(identity: String, value: String?) {
        storeUnsafe(identity, value)
        if (identity == INDEX) return
        val known = indexUnsafe()
        val changed = if (value == null) known.remove(identity) else known.add(identity)
        if (changed) storeUnsafe(INDEX, WireJson.encodeToString(known.toSet()))
    }

    private fun storeUnsafe(identity: String, value: String?) {
        val file = file(identity)
        if (value == null) {
            file.delete()
            return
        }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, key)
        cipher.updateAAD(identity.toByteArray())
        val bytes = cipher.iv + cipher.doFinal(value.toByteArray())
        val stream = file.startWrite()
        try {
            stream.write(bytes)
            file.finishWrite(stream)
        } catch (error: Throwable) {
            file.failWrite(stream)
            throw error
        }
    }

    // Acquire on the caller before dispatching IO so successive UI actions retain their order.
    private suspend fun <T> storage(block: () -> T): T =
        lock.withLock { withContext(Dispatchers.IO) { block() } }

    suspend fun read(identity: String): String? = storage { readUnsafe(identity) }

    suspend fun write(identity: String, value: String?) = storage { writeUnsafe(identity, value) }

    /** Whether records written before the index existed are still on disk, unnamed. */
    suspend fun hasUnindexed(): Boolean = storage {
        val named = (indexUnsafe() + INDEX).map { file(it).baseFile.name }.toSet()
        directory.listFiles().orEmpty().any { it.name.removeSuffix(".new").removeSuffix(".bak") !in named }
    }

    private fun adoptUnsafe(identities: Collection<String>) {
        val known = indexUnsafe()
        val found = identities.filter { it != INDEX && it !in known && file(it).baseFile.exists() }
        if (found.isEmpty()) return
        known.addAll(found)
        storeUnsafe(INDEX, WireJson.encodeToString(known.toSet()))
    }

    /**
     * Names records written before the index existed: each of [identities] that has a record
     * joins the index. File names are one-way hashes, so this is how old records get known.
     */
    suspend fun adopt(identities: Collection<String>) = storage { adoptUnsafe(identities) }

    /**
     * Removes the account's records, which [accountScoped] picks out of the index, after adopting
     * whichever of [legacy] predate it. Records still unnamed are kept: nothing proves they are the
     * account's rather than a directly paired computer's.
     */
    suspend fun wipeAccount(accountScoped: (String) -> Boolean, legacy: Collection<String>) = storage {
        adoptUnsafe(legacy)
        val known = indexUnsafe()
        val removed = known.filter(accountScoped).toSet()
        removed.forEach { identity ->
            val record = file(identity)
            record.delete()
            // AtomicFile keeps its in-progress and backup copies beside the record.
            listOf(".new", ".bak").forEach { File(directory, record.baseFile.name + it).delete() }
        }
        known.removeAll(removed)
        storeUnsafe(INDEX, WireJson.encodeToString(known.toSet()))
    }

    private fun prepareIntentUnsafe(
        identity: String,
        body: kotlinx.serialization.json.JsonObject,
        prompt: String? = null,
        id: String? = null,
    ): kotlinx.serialization.json.JsonElement {
        val stored = readUnsafe(identity)?.let(WireJson::parseToJsonElement)
        require(stored == null || stored.field("body") == body) {
            "A previous request has an uncertain outcome. Refresh and retry the same selections first."
        }
        return stored
            ?: obj(
                    "id" to (id ?: java.util.UUID.randomUUID().toString()).json(),
                    "body" to body,
                    "prompt" to prompt?.json(),
                )
                .also { writeUnsafe(identity, it.toString()) }
    }

    suspend fun prepareIntent(
        identity: String,
        body: kotlinx.serialization.json.JsonObject,
        idField: String = "idempotencyKey",
        id: String? = null,
    ): kotlinx.serialization.json.JsonObject = storage {
        val record = prepareIntentUnsafe(identity, body, id = id)
        kotlinx.serialization.json.JsonObject(
            body + (idField to requireNotNull(record.text("id")).json())
        )
    }

    /** The first prompt is atomically bound to the operation, without locking later text edits. */
    suspend fun prepareChatIntent(
        identity: String,
        body: kotlinx.serialization.json.JsonObject,
        prompt: String,
    ): Pair<kotlinx.serialization.json.JsonObject, String> = storage {
        val record = prepareIntentUnsafe(identity, body, prompt)
        kotlinx.serialization.json.JsonObject(
            body + ("operationId" to requireNotNull(record.text("id")).json())
        ) to (record.text("prompt") ?: prompt)
    }

    private fun metadataUnsafe(identity: String): SessionMetadata {
        val encoded = readUnsafe("archive:$identity") ?: return SessionMetadata()
        val decoded = decodeSessionMetadata(encoded)
        if (decoded.legacyMessages != null) {
            val existing = readUnsafe("history:$identity")
            // Validate before removing the old copy; unreadable data is never replaced implicitly.
            if (existing != null) WireJson.decodeFromString<List<Message>>(existing)
            else writeUnsafe("history:$identity", WireJson.encodeToString(decoded.legacyMessages))
            writeUnsafe("archive:$identity", WireJson.encodeToString(decoded.metadata))
        }
        return decoded.metadata
    }

    private fun historyUnsafe(identity: String): List<Message> =
        readUnsafe("history:$identity")?.let { WireJson.decodeFromString<List<Message>>(it) }
            ?: emptyList()

    suspend fun readMetadata(identity: String): SessionMetadata = storage {
        metadataUnsafe(identity)
    }

    suspend fun readHistory(identity: String): List<Message> = storage { historyUnsafe(identity) }

    suspend fun archive(identity: String): SessionArchive = storage {
        SessionArchive(metadataUnsafe(identity), historyUnsafe(identity))
    }

    /** Draft/outbox writes never read or serialize the potentially large history file. */
    suspend fun updateMetadata(
        identity: String,
        update: (SessionMetadata) -> SessionMetadata,
    ): SessionMetadata = storage {
        update(metadataUnsafe(identity)).also {
            writeUnsafe("archive:$identity", WireJson.encodeToString(it))
        }
    }

    suspend fun saveHistory(identity: String, messages: List<Message>) = storage {
        writeUnsafe("history:$identity", WireJson.encodeToString(messages))
    }

    /** Where cloud messages on their way are kept: each chat's rows beside its draft. */
    val outbox =
        object : OutboxStore {
            override suspend fun conversations(): Set<String> = storage { outboxUnsafe() }

            override suspend fun remember(conversation: String) = storage {
                val known = outboxUnsafe()
                if (conversation !in known) writeUnsafe(OUTBOX, WireJson.encodeToString(known + conversation))
            }

            override suspend fun read(conversation: String) = readMetadata(conversation)

            override suspend fun update(conversation: String, change: (SessionMetadata) -> SessionMetadata) =
                updateMetadata(conversation, change)
        }

    /** [owner]'s cloud chats in which the released app left messages waiting, with what it saved for each. */
    suspend fun releasedPending(owner: String): Map<String, SessionMetadata> = storage {
        indexUnsafe()
            .toList()
            .filter { it.startsWith("archive:$owner") }
            .associate { it.removePrefix("archive:") to metadataUnsafe(it.removePrefix("archive:")) }
            .filterValues { it.pending.isNotEmpty() }
    }

    /** Moves them into the outbox, in one write: see [carried]. */
    suspend fun carryPending(conversation: String, organizationId: String?, settings: kotlinx.serialization.json.JsonElement?) = storage {
        val carried = metadataUnsafe(conversation).carried(conversation, organizationId, settings) ?: return@storage
        val known = outboxUnsafe()
        if (conversation !in known) writeUnsafe(OUTBOX, WireJson.encodeToString(known + conversation))
        writeUnsafe("archive:$conversation", WireJson.encodeToString(carried))
    }

    private fun outboxUnsafe(): Set<String> =
        readUnsafe(OUTBOX)?.let { WireJson.decodeFromString<Set<String>>(it) }.orEmpty()

    private companion object {
        const val INDEX = "vault-index"
        const val OUTBOX = "outbox-conversations"
    }
}
