package sh.zuse.android

import android.app.Application

class ZuseApplication : Application() {
    override fun onCreate() {
        super.onCreate()
        ru.noties.jlatexmath.JLatexMathAndroid.init(this)
        AIConsent.init(this)
        NewChatMemory.init(this)
        registerPullRequestPanes()
        registerInternPanes()
        sh.zuse.core.PairedNetwork.routesDirectory = filesDir.resolve("paired-routes").path
        TailnetController.init(this)
        progress.start()
    }

    val uiParser by lazy { NativeUiParser(this) }
    val vault by lazy { Vault(this) }
    val account by lazy { Account(vault) }
    val tunnels by lazy { SshTunnels(vault) }
    val network = PhoneNetwork()
    val progress by lazy { LiveProgress(this) }
    val homeWidgets by lazy { HomeWidgets(this) }
    val shares by lazy { sh.zuse.core.ShareInbox(filesDir.resolve("shares")) }

    /** Cloud messages on their way: theirs to send for as long as the app lives, whatever is on screen. */
    val outbox by lazy {
        sh.zuse.core.MessageOutbox(
            vault.outbox,
            { row, method, path, body ->
                sh.zuse.core.CloudClient(
                        BuildConfig.API_URL,
                        account::token,
                        allowLoopbackHttp = BuildConfig.DEBUG && BuildConfig.DEPLOYMENT_PROFILE == "staging",
                        organizationId = row.organizationId,
                    )
                    .answer(method, path, body)
            },
            log = { android.util.Log.i("zuse-outbox", it) },
        )
    }
}
