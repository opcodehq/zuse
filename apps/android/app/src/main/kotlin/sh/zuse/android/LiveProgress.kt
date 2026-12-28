package sh.zuse.android

import android.content.Context
import android.util.Log
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import com.google.firebase.FirebaseApp
import com.google.firebase.FirebaseOptions
import com.google.firebase.messaging.FirebaseMessaging
import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import java.util.UUID
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withTimeoutOrNull
import kotlinx.serialization.Serializable
import kotlinx.serialization.encodeToString
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonPrimitive
import sh.zuse.core.*

/**
 * Running chats in a notification and a widget, right while Zuse is closed too. This registers the
 * phone with the account's server, which pushes what changes, and asks each computer to report its
 * chats there. Their titles are closed with a key only this phone and the computer have.
 */
class LiveProgress(private val app: ZuseApplication) {
    /** What the app needs to receive pushes; the server hands it out. */
    @Serializable
    private data class Setup(val project: String, val sender: String, val app: String, val apiKey: String)

    private val settings = app.getSharedPreferences("zuse-progress", Context.MODE_PRIVATE)
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    var on by mutableStateOf(settings.getBoolean("on", true))
        private set

    /** Off: pictures come without titles. */
    var showsNames by mutableStateOf(settings.getBoolean("names", true))
        private set

    /** Whether the server can push to Android phones; null until it said so. */
    var offered by mutableStateOf<Boolean?>(null)
        private set

    /** Something runs and Android has not been asked yet whether Zuse may say so. */
    var asksToNotify by mutableStateOf(false)
        private set

    /** The connections to the person's own computers. */
    var computers: () -> List<RpcClient> = { emptyList() }

    /** While Zuse is on screen it needs no alerts. */
    var foreground = false
        set(value) {
            field = value
            if (value) {
                ProgressNotifications.clearAlerts(app)
                refresh()
            }
        }

    private val keeping = Mutex()
    private var syncing: Job? = null
    private var outdated = false
    /** Connections whose computer reports to this phone. */
    private val followed = java.util.Collections.newSetFromMap(java.util.WeakHashMap<RpcClient, Boolean>())

    /** This phone, to the server and to computers. */
    private val phoneId: String by lazy {
        settings.getString("phone", null)
            ?: UUID.randomUUID().toString().also { settings.edit().putString("phone", it).apply() }
    }

    /** Kept, so a phone turned off while offline still leaves the server later. */
    private var registered: Boolean
        get() = settings.getBoolean("registered", false)
        set(value) = settings.edit().putBoolean("registered", value).apply()

    /** A push can start the app; the service needs its setup before that. */
    fun start() {
        settings.getString("setup", null)?.let { connect(WireJson.decodeFromString<Setup>(it)) }
    }

    /** Registers whatever changed, and gets the picture as it is now. */
    fun refresh() {
        outdated = true
        if (syncing?.isActive == true) return
        syncing =
            scope.launch {
                while (outdated) {
                    outdated = false
                    try {
                        sync()
                    } catch (failure: CancellationException) {
                        throw failure
                    } catch (failure: Exception) {
                        // The next look at the app tries again.
                        Log.i("zuse-progress", "Not registered: ${failure.message}")
                    }
                }
            }
    }

    fun turn(on: Boolean) {
        this.on = on
        settings.edit().putBoolean("on", on).apply()
        if (!on) scope.launch { clear() }
        refresh()
    }

    fun showNames(show: Boolean) {
        showsNames = show
        settings.edit().putBoolean("names", show).apply()
        // At once, and offline too: the server hears of it when it can.
        scope.launch { latest()?.let { keep(it) } }
        refresh()
    }

    /** The person answered Android's question, one way or the other. */
    fun askedToNotify() {
        asksToNotify = false
        settings.edit().putBoolean("asked", true).apply()
        scope.launch { draw() }
    }

    /** A computer is connected and can be asked for its chats. */
    fun connected(client: RpcClient) {
        if (on && registered) scope.launch { follow(client) }
    }

    /**
     * Leaves nothing of the account on the phone. Offline, the server learns it from Google with
     * its next push.
     */
    suspend fun signOut() {
        val leaves = registered
        registered = false
        clear()
        if (leaves) withTimeoutOrNull(3_000) { runCatching { unregister() } }
        registered = false
    }

    // The server and the computers

    private val server
        get() =
            CloudClient(
                BuildConfig.API_URL,
                app.account::token,
                allowLoopbackHttp = BuildConfig.DEBUG && BuildConfig.DEPLOYMENT_PROFILE == "staging",
            )

    private suspend fun sync() {
        // A new token can arrive while nothing else of the app runs.
        if (!app.account.signedIn) app.account.hydrate()
        if (!app.account.signedIn) return
        if (!on) {
            if (registered) unregister()
            return
        }
        val setup =
            try {
                server.request("/v1/cloud/phone-progress").field("android")
            } catch (failure: HttpRequestFailure) {
                // A server from before this.
                if (failure.status != 404) throw failure
                null
            }
        if (setup == null || setup is JsonNull) {
            offered = false
            return
        }
        settings.edit().putString("setup", setup.toString()).apply()
        connect(setup.decode<Setup>())
        offered = true
        val answer =
            server.request(
                "/v1/cloud/phone-progress/phones/$phoneId",
                "PUT",
                obj(
                    "platform" to JsonPrimitive("android"),
                    "pushToken" to JsonPrimitive(pushToken()),
                    "hideNames" to JsonPrimitive(!showsNames),
                ),
            )
        if (!on || !app.account.signedIn) return
        registered = true
        keep(answer.decode<ProgressUpdate>())
        computers().forEach { follow(it) }
    }

    private suspend fun unregister() {
        val stop = obj("phone" to JsonPrimitive(phoneId))
        computers().forEach { runCatching { it.call(FOLLOW, stop, 2_000) } }
        followed.clear()
        server.request("/v1/cloud/phone-progress/phones/$phoneId", "DELETE")
        registered = false
    }

    /**
     * An older computer doesn't know the method; its chats stay off the phone. Anyone who didn't
     * answer is asked again with the next refresh.
     */
    private suspend fun follow(client: RpcClient) {
        if (!followed.add(client)) return
        val key =
            keeping.withLock {
                savedKey() ?: ProgressKey.create().also { app.vault.write(KEY, it.encoded) }
            }
        runCatching {
            client.call(FOLLOW, obj("phone" to JsonPrimitive(phoneId), "key" to JsonPrimitive(key.encoded)))
        }.onFailure { followed.remove(client) }
    }

    private fun connect(setup: Setup) {
        if (FirebaseApp.getApps(app).isNotEmpty()) return
        FirebaseApp.initializeApp(
            app,
            FirebaseOptions.Builder()
                .setProjectId(setup.project)
                .setGcmSenderId(setup.sender)
                .setApplicationId(setup.app)
                .setApiKey(setup.apiKey)
                .build(),
        )
    }

    private suspend fun pushToken(): String = suspendCancellableCoroutine { waiting ->
        FirebaseMessaging.getInstance().token.addOnCompleteListener { task ->
            waiting.resumeWith(runCatching { task.result })
        }
    }

    // On screen

    /** A push arrived. */
    suspend fun received(message: String) {
        // Signed out or turned off since it was sent.
        if (!registered) return
        keep(WireJson.decodeFromString<ProgressUpdate>(message))
    }

    /** What the phone was last told, with the titles it can open. */
    suspend fun latest(): ProgressUpdate? =
        app.vault.read(LATEST)?.let { runCatching { WireJson.decodeFromString<ProgressUpdate>(it) }.getOrNull() }

    /** Shows [update] unless a later one is here already: pushes can overtake each other. */
    private suspend fun keep(update: ProgressUpdate) {
        keeping.withLock {
            val before = latest()
            if (before != null && before.at > update.at) return
            val opened =
                if (showsNames) savedKey()?.open(update.picture) ?: update.picture else update.picture.withoutNames()
            app.vault.write(LATEST, WireJson.encodeToString(update.copy(picture = opened)))
        }
        draw(alert = !foreground)
    }

    /** Made-up chats for the debug preview: [count] of them, and with more than one the first waits. */
    internal suspend fun showSamples(count: Int) {
        val now = System.currentTimeMillis()
        val chats =
            listOf("Fix the login page", "Update the setup guide", "Add dark mode to the charts").take(count).mapIndexed { at, title ->
                val state = if (at == 0 && count > 1) ProgressState.Waiting else ProgressState.Working
                ProgressChat("preview-$at", state, now - (at * 7 + 4) * 60_000L, title)
            }
        val waiting = chats.count { it.state == ProgressState.Waiting }
        keep(ProgressUpdate(ProgressPicture(chats, chats.size - waiting, waiting), now, chats.firstOrNull { waiting > 0 }?.id))
    }

    private suspend fun draw(alert: Boolean = false) {
        val update = latest()
        val allowed = ProgressNotifications.show(app, update, alert)
        if (!allowed && foreground && update?.picture?.live == true && !settings.getBoolean("asked", false))
            asksToNotify = true
        ProgressWidget.redraw(app)
    }

    private suspend fun clear() {
        keeping.withLock {
            app.vault.write(LATEST, null)
            app.vault.write(KEY, null)
        }
        followed.clear()
        settings.edit().remove("setup").apply()
        if (FirebaseApp.getApps(app).isNotEmpty()) FirebaseMessaging.getInstance().deleteToken()
        draw()
    }

    private suspend fun savedKey(): ProgressKey? = app.vault.read(KEY)?.let(ProgressKey::parse)

    private companion object {
        const val FOLLOW = "FollowPhoneProgress"
        const val LATEST = "progress"
        const val KEY = "progress-key"
    }
}

/** Receives what Google's push service has for the app, which may only just have started for it. */
class ProgressMessages : FirebaseMessagingService() {
    private val progress
        get() = (application as ZuseApplication).progress

    override fun onNewToken(token: String) = progress.refresh()

    override fun onMessageReceived(message: RemoteMessage) {
        val sent = message.data["progress"] ?: return
        // On a thread of its own, and the app may be stopped once this returns.
        runBlocking { runCatching { progress.received(sent) } }
    }
}
